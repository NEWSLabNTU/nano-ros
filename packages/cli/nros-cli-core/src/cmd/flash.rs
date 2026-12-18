//! `nros flash`: program a real board, then optionally watch its console
//! (RFC-0118 D2, D6, D7).
//!
//! 1. Resolve the flash plan for the one image the selection names
//!    ([`run_plan::select_target`], the target resolution every target verb
//!    shares), with the port and probe from RFC-0118 D6's ladder
//!    ([`run_plan::bench_for`]); or read `--plan <file>` as written.
//! 2. Build the image if it is stale (not under `--plan`).
//! 3. Run the plan's `prepare` steps ([`crate::cmd::prepare`]).
//! 4. Flash through the plan's runner.
//! 5. With `--monitor`, hand the same port to the console runner
//!    ([`run_plan::console_of`]) and grade `--expect` over the console.
//!
//! Steps 4 and 5 go through [`crate::cmd::run_exec::execute`], so a flash
//! and a console get `nros run`'s process group, capture, grading and exit
//! codes; nothing here reimplements them.

use std::path::PathBuf;

use nros_extension::{
    exit,
    plan::{RunPlan, Verb},
};

use crate::cmd::{
    run_exec::{self, ConsoleSink, ExecArgs, Execution},
    run_plan::{self, Inputs, Invocation, Selection},
};

/// `nros flash` — program an image onto a real board.
#[derive(clap::Args, Debug, Clone)]
pub struct Args {
    /// The image to flash (`<image>` or `<bringup>:<image>`), as `nros build`
    /// names it. Omitted: the workspace's one image.
    #[arg(add = clap_complete::ArgValueCandidates::new(crate::cmd::complete::images))]
    pub image: Option<String>,
    /// Workspace root (auto-detected from cwd if omitted).
    #[arg(long)]
    pub workspace: Option<PathBuf>,
    /// nano-ros checkout (auto-detected if omitted).
    #[arg(long)]
    pub nano_ros_path: Option<PathBuf>,
    /// Print the resolved plan(s) and do nothing.
    #[arg(long)]
    pub dry_run: bool,
    /// Add the ladder rung that supplied each field.
    #[arg(long)]
    pub why: bool,
    /// Print the plan as the JSON a runner is handed, not TOML.
    #[arg(long)]
    pub json: bool,
    /// The board's serial device (else `NROS_PORT`, the bench file, or the
    /// one attached device matching the board).
    #[arg(long)]
    pub port: Option<String>,
    /// The debug probe's serial number.
    #[arg(long)]
    pub probe: Option<String>,
    /// The program, when the image's owned entry builds several (one image
    /// each), as `nros run --exec` takes it. Omitted: the one the bringup's
    /// launch file names, or the entry's only program.
    #[arg(long = "exec", value_name = "NAME")]
    pub program: Option<String>,
    /// The flash method's own runner (`west flash --runner jlink`).
    #[arg(long)]
    pub runner: Option<String>,
    /// Never wait for a person: a step that needs one fails instead.
    #[arg(long)]
    pub no_prompt: bool,
    /// After flashing, watch the board's console on the same port.
    #[arg(long)]
    pub monitor: bool,
    /// With `--monitor`: how the console is graded (issue 2863: the flags
    /// `nros run` takes).
    #[command(flatten)]
    pub grade: run_exec::GradeArgs,
    /// The Zephyr workspace the implicit `nros build` of a stale image uses,
    /// as `nros build --zephyr-workspace` takes it.
    #[arg(long, value_name = "DIR")]
    pub zephyr_workspace: Option<PathBuf>,
    /// Stop after SECONDS: the console with `--monitor`, and any wait a
    /// prepare step makes.
    #[arg(long, value_name = "SECONDS")]
    pub timeout: Option<f64>,
    /// With `--monitor`: what serves the image's link on this host (`auto`,
    /// `none`, or a running router's locator).
    #[arg(long, value_name = "auto|none|LOCATOR", default_value = "auto")]
    pub router: String,
    /// Flash this plan file as written: resolve nothing, build nothing.
    #[arg(long, value_name = "FILE")]
    pub plan: Option<PathBuf>,
    /// Arguments for the flasher, after `--`.
    #[arg(last = true)]
    pub passthrough: Vec<String>,
    /// `--base-paths`, as `nros build` takes it (phase-527 W2d).
    #[command(flatten)]
    pub sources: crate::cmd::build::BasePathsArgs,
}

impl Args {
    fn selection(&self) -> Selection {
        Selection {
            workspace: self.workspace.clone(),
            nano_ros_path: self.nano_ros_path.clone(),
            image: self.image.clone(),
            base_paths: self.sources.base_paths.clone(),
            zephyr_workspace: self.zephyr_workspace.clone(),
        }
    }

    /// The flash phase: no grading, no router.
    fn flash_exec(&self) -> ExecArgs {
        ExecArgs {
            router: "none".into(),
            sources: self.sources.clone(),
            ..ExecArgs::default()
        }
    }

    /// The console phase: the user's grading and router.
    fn console_exec(&self) -> ExecArgs {
        ExecArgs {
            grade: self.grade.clone(),
            timeout: self.timeout,
            router: self.router.clone(),
            sources: self.sources.clone(),
            ..ExecArgs::default()
        }
    }
}

fn exit_with(code: u8) -> ! {
    use std::io::Write;
    let _ = std::io::stdout().flush();
    std::process::exit(i32::from(code));
}

fn unresolved(msg: &str) -> ! {
    eprintln!("nros flash: {msg}");
    exit_with(exit::PLAN_UNRESOLVED);
}

/// The bench rung `bench_for` answered, or, for a dry run, the bench
/// without a port and the reason it did not resolve. A dry run prints its
/// plan whatever the port ladder says; a real flash stops on it (RFC-0118
/// D2's exit 3). `probe` is the bench entry's, which the refusal lost.
fn bench_or_note(
    found: Result<run_plan::Bench, run_plan::ResolveError>,
    dry_run: bool,
    probe: Option<String>,
) -> Result<(run_plan::Bench, Option<String>), run_plan::ResolveError> {
    match found {
        Ok(b) => Ok((b, None)),
        Err(e) if dry_run => Ok((run_plan::Bench { port: None, probe }, Some(e.to_string()))),
        Err(e) => Err(e),
    }
}

/// The dry run's line for a serial console with no port: what a real flash
/// would stop on, as TOML comments so the plan text still parses. `None` when
/// the plan has a port or its console is not serial.
fn unresolved_port_line(plan: &RunPlan, reason: Option<&str>) -> Option<String> {
    if plan.console.kind != nros_extension::plan::ConsoleKind::Serial || plan.console.port.is_some()
    {
        return None;
    }
    let reason = reason.unwrap_or(
        "no `--port`, no `NROS_PORT`, no bench entry for the board, and no attached \
         device matches it. Pass `--port`, or record the board with `nros bench scan`.",
    );
    let mut out = String::from("# console.port: unresolved");
    for l in reason.lines() {
        out.push_str("\n#   ");
        out.push_str(l);
    }
    Some(out)
}

/// The flash plan, the console plan `--monitor` opens after it, and (dry run
/// only) why the port did not resolve.
fn plans(args: &Args) -> (RunPlan, Option<String>) {
    if let Some(file) = &args.plan {
        let mut plan = RunPlan::read(file).unwrap_or_else(|e| unresolved(&e.to_string()));
        if plan.verb != Verb::Flash {
            unresolved(&format!(
                "{} is a `{}` plan; `nros flash` executes `flash` plans",
                file.display(),
                plan.verb
            ));
        }
        if let Some(p) = &args.port {
            plan.console.port = Some(p.clone());
        }
        if !args.passthrough.is_empty() {
            plan.passthrough = args.passthrough.clone();
        }
        return (plan, None);
    }
    let one =
        run_plan::select_target(&args.selection(), "flash").unwrap_or_else(|e| unresolved(&e));
    // Build before planning, as `nros run` does: the plan reads what the
    // build wrote (the west build's Zephyr tree, its artifacts).
    if !args.dry_run {
        run_exec::build_or_exit("nros flash", &args.selection(), &one.qualified);
    }
    let descriptor = one.descriptor.as_ref().expect("select_target checked it");
    let invocation = Invocation {
        // RFC-0118 D6: `--port`, then `NROS_PORT`, both the invocation rung.
        port: args
            .port
            .clone()
            .or_else(|| std::env::var("NROS_PORT").ok().filter(|p| !p.is_empty())),
        probe: args.probe.clone(),
        runner: args.runner.clone(),
        passthrough: args.passthrough.clone(),
        // A flash target runs on silicon: no QEMU, no icount.
        icount: None,
    };
    let (bench, port_note) = match crate::cmd::bench::Machine::load() {
        Ok(machine) => bench_or_note(
            run_plan::bench_for(
                Verb::Flash,
                &one.board,
                descriptor,
                &one.run_tables,
                &invocation,
                &machine,
            ),
            args.dry_run,
            machine.file.entry(&one.board).and_then(|e| e.probe.clone()),
        )
        .unwrap_or_else(|e| unresolved(&e.to_string())),
        Err(e) if args.dry_run => (
            run_plan::Bench::default(),
            Some(format!("reading this machine's bench: {e:#}")),
        ),
        Err(e) => unresolved(&format!("reading this machine's bench: {e:#}")),
    };
    let mut plan = run_plan::resolve(
        Verb::Flash,
        Inputs {
            image: &one.qualified,
            board: &one.board,
            descriptor,
            output: one.output.as_ref(),
            tables: &one.run_tables,
            bench: &bench,
            invocation: &invocation,
            // phase-583 W2 -- the launch's choice of program, as `nros run`'s.
            exec: args.program.as_deref().or(one.launch_exec.as_deref()),
        },
    )
    .unwrap_or_else(|e| unresolved(&e.to_string()));
    // Issue 2381 -- `--monitor`'s router reads the RMW's declared host peer,
    // as `nros run`'s does.
    let ws = args
        .selection()
        .workspace
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_default();
    let peer = run_exec::declared_host_peer(&ws, one.rmw.as_deref());
    run_exec::attach_host_peer(&mut plan, one.rmw.as_deref(), &peer);
    // GitHub #5490 -- a command template's `{tool:<name>}` names a script
    // nano-ros ships (`scripts/runners/`).
    let root = crate::orchestration::nano_ros_root::resolve(args.nano_ros_path.clone(), &ws);
    for note in run_plan::attach_script_tools(&mut plan, root.as_deref()) {
        eprintln!("nros flash: {note}");
    }
    (plan, port_note)
}

/// The console plan for `--monitor`: the flash plan's board on the same port.
#[must_use]
pub fn monitor_plan(flash: &RunPlan) -> RunPlan {
    let mut c = flash.clone();
    run_plan::console_of(&mut c);
    // A flasher's arguments are not the console's.
    c.passthrough.clear();
    c
}

/// `nros flash`.
///
/// # Errors
///
/// Never returns an error; every failure is an exit code (RFC-0118 D2).
pub fn run(args: Args) -> eyre::Result<()> {
    let (plan, port_note) = plans(&args);
    let console = args.monitor.then(|| monitor_plan(&plan));
    if args.dry_run {
        print!("{}", run_plan::render_plan_text(&plan, args.why, args.json));
        // A real flash would stop here; the dry run says so and goes on.
        if let Some(line) = unresolved_port_line(&plan, port_note.as_deref()) {
            if args.json {
                eprintln!(
                    "nros flash: {}",
                    line.replace("\n#   ", "\n  ").trim_start_matches("# ")
                );
            } else {
                println!("{line}");
            }
        }
        if let Some(c) = &console {
            if !args.json {
                println!("\n# --monitor: then the console");
            }
            print!("{}", run_plan::render_plan_text(c, args.why, args.json));
        }
        return Ok(());
    }
    let sel = args.selection();
    let ws = sel
        .workspace
        .clone()
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let ws = ws.canonicalize().unwrap_or(ws);
    let nano_ros_root =
        crate::orchestration::nano_ros_root::resolve(sel.nano_ros_path.clone(), &ws);
    exit_with(flash_and_monitor(
        &plan,
        console.as_ref(),
        &args,
        &Execution {
            ws: &ws,
            nano_ros_root: nano_ros_root.as_deref(),
            exec: &args.flash_exec(),
            runner: None,
        },
        &crate::cmd::prepare::Host::real(),
    ));
}

/// Prepare, flash, then (with a console plan) watch. Returns the exit code.
/// `x.runner`, when set, is used for both phases (a test's fake runner).
pub fn flash_and_monitor(
    plan: &RunPlan,
    console: Option<&RunPlan>,
    args: &Args,
    x: &Execution<'_>,
    host: &crate::cmd::prepare::Host,
) -> u8 {
    let timeout = match args.timeout {
        Some(t) if t.is_finite() && t > 0.0 => Some(std::time::Duration::from_secs_f64(t)),
        Some(t) => {
            eprintln!("nros flash: `--timeout {t}` must be a positive number of seconds");
            return exit::PLAN_UNRESOLVED;
        }
        None => None,
    };
    let opts = crate::cmd::prepare::Options::from_verb(args.no_prompt, timeout);
    if let Err(e) =
        crate::cmd::prepare::execute(&plan.prepare, &opts, host, &mut std::io::stderr(), None)
    {
        eprintln!("nros flash: {e}");
        return e.exit_code();
    }
    let Some(c) = console else {
        return run_exec::execute(plan, x);
    };
    let console_exec = args.console_exec();
    let cx = Execution {
        exec: &console_exec,
        ..x.clone()
    };
    // Issue 3047 -- the console opens BEFORE the flash when the flash cannot
    // need its port, so the boot that the flasher's reset starts is seen.
    let runner = run_plan::flash_runner(plan);
    if runner
        .as_deref()
        .is_some_and(nros_extension::flash_runner::leaves_the_console_port_alone)
    {
        // A probe whose console is a function of its own USB device can
        // drop off the bus while it flashes and resets the target: the
        // console reopens the same path, for as long as a flash may take.
        let mut c = c.clone();
        c.args
            .entry("reconnect_secs".into())
            .or_insert_with(|| CONSOLE_FIRST_RECONNECT_SECS.to_string());
        let c = &c;
        let gate = run_exec::Gate::default();
        return std::thread::scope(|sc| {
            let console = sc.spawn(|| {
                run_exec::execute_report_gated(c, &cx, ConsoleSink::Terminal, Some(&gate))
            });
            let code = run_exec::execute(plan, x);
            if code == exit::SUCCESS {
                gate.open();
            } else {
                gate.shut();
            }
            let watched = console.join().map_or(exit::RUNNER_FAILED, |r| r.code);
            if code == exit::SUCCESS { watched } else { code }
        });
    }
    let code = run_exec::execute(plan, x);
    if code != exit::SUCCESS {
        return code;
    }
    eprintln!(
        "nros flash: the console opens after the flash ({}), so what the board printed while \
         it booted from the flasher's reset may be missing",
        runner.map_or_else(
            || "the flasher may use the console's port".to_string(),
            |r| format!("flash runner `{r}` may use the console's port")
        )
    );
    run_exec::execute(c, &cx)
}

/// How long a console opened before a flash waits for its port to come back
/// when the probe drops off the bus, in seconds: a flash's length, not a
/// reset's.
const CONSOLE_FIRST_RECONNECT_SECS: u32 = 30;

#[cfg(test)]
mod tests {
    use super::*;
    use nros_extension::plan::{Console, ConsoleKind, PrepareStep, RunnerRef, Target};
    use std::{collections::BTreeMap, path::Path};

    fn flash_plan(port: &str) -> RunPlan {
        RunPlan {
            protocol: 1,
            image: "blinky".into(),
            artifacts: BTreeMap::new(),
            build_dir: None,
            verb: Verb::Flash,
            runner: RunnerRef {
                package: "nros_runner_fake".into(),
                name: "fake".into(),
            },
            target: Target {
                flasher: Some("fake".into()),
                ..Target::default()
            },
            console: Console {
                kind: ConsoleKind::Serial,
                port: Some(port.into()),
                baud: Some(115_200),
                command: None,
            },
            link: None,
            args: BTreeMap::new(),
            tools: BTreeMap::new(),
            passthrough: vec!["--erase".into()],
            prepare: Vec::new(),
            provenance: BTreeMap::new(),
        }
    }

    fn args() -> Args {
        Args {
            program: None,
            image: None,
            workspace: None,
            nano_ros_path: None,
            dry_run: false,
            why: false,
            json: false,
            port: None,
            probe: None,
            runner: None,
            no_prompt: true,
            monitor: true,
            grade: Default::default(),
            zephyr_workspace: None,
            timeout: Some(5.0),
            router: "none".into(),
            sources: Default::default(),
            plan: None,
            passthrough: Vec::new(),
        }
    }

    /// A fake runner for both verbs. `flash` records its plan's port and
    /// passthrough in `<dir>/flashed`; `console` prints the port it was
    /// handed, then the board's banner.
    fn fake(dir: &Path, flash_exit: u8) -> PathBuf {
        let p = dir.join("fake-runner");
        crate::test_support::write_executable_stub(
            &p,
            &format!(
                "#!/bin/sh\n\
                 if [ \"$1\" = describe ]; then\n\
                 echo '{{\"protocol\":[1],\"verbs\":[\"flash\",\"console\"],\"needs\":[]}}'; exit 0\n\
                 fi\n\
                 port=$(sed -n 's/.*\"port\": \"\\([^\"]*\\)\".*/\\1/p' \"$3\")\n\
                 case \"$1\" in\n\
                 flash) grep -c -- '--erase' \"$3\" > {d}/erased; echo \"$port\" > {d}/flashed; \
                 echo flashing; exit {flash_exit} ;;\n\
                 console) grep -c -- '--erase' \"$3\" > {d}/console-erased; \
                 echo \"console on $port\"; echo 'Booted: ready'; sleep 30 ;;\n\
                 esac\n\
                 exit 2\n",
                d = dir.display()
            ),
        );
        p
    }

    fn go(dir: &Path, plan: &RunPlan, a: &Args, runner: PathBuf) -> u8 {
        let _g = crate::target_session::tests::FLAG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let console = a.monitor.then(|| monitor_plan(plan));
        let flash = a.flash_exec();
        flash_and_monitor(
            plan,
            console.as_ref(),
            a,
            &Execution {
                ws: dir,
                nano_ros_root: None,
                exec: &flash,
                runner: Some(runner),
            },
            &crate::cmd::prepare::Host::under(dir),
        )
    }

    #[test]
    fn flash_then_monitor_hands_on_the_same_port() {
        let d = tempfile::tempdir().unwrap();
        let r = fake(d.path(), 0);
        let mut a = args();
        a.grade.expect = vec!["Booted: ready".into()];
        assert_eq!(go(d.path(), &flash_plan("/dev/ttyACM7"), &a, r), 0);
        let read = |f: &str| std::fs::read_to_string(d.path().join(f)).unwrap();
        assert_eq!(read("flashed").trim(), "/dev/ttyACM7");
        // The flasher got the arguments after `--`; the console did not.
        assert_eq!(read("erased").trim(), "1");
        assert_eq!(read("console-erased").trim(), "0");
        let run = run_exec::run_dir(d.path(), "blinky");
        let console = std::fs::read_to_string(run.join("console.log")).unwrap();
        assert!(console.contains("console on /dev/ttyACM7"), "{console}");
        assert!(!console.contains("flashing"), "{console}");
        let flash_log = std::fs::read_to_string(run.join("flash.log")).unwrap();
        assert!(flash_log.contains("flashing"), "{flash_log}");
    }

    /// A fake probe runner: its `console` marks that it is up and prints the
    /// boot banner at once; its `flash` notes whether the console was already
    /// up, takes a second, then exits `flash_exit`.
    fn fake_probe(dir: &Path, flash_exit: u8) -> PathBuf {
        let p = dir.join("fake-probe-runner");
        crate::test_support::write_executable_stub(
            &p,
            &format!(
                "#!/bin/sh\n\
                 if [ \"$1\" = describe ]; then\n\
                 echo '{{\"protocol\":[1],\"verbs\":[\"flash\",\"console\"],\"needs\":[]}}'; exit 0\n\
                 fi\n\
                 case \"$1\" in\n\
                 flash) i=0; while [ ! -e {d}/console-up ] && [ $i -lt 100 ]; do sleep 0.05; i=$((i+1)); done; \
                 [ -e {d}/console-up ] && echo yes > {d}/saw-console; sleep 1; echo flashing; exit {flash_exit} ;;\n\
                 console) echo $$ > {d}/console-pid; touch {d}/console-up; echo 'Booted: ready'; exec sleep 600 ;;\n\
                 esac\n\
                 exit 2\n",
                d = dir.display()
            ),
        );
        p
    }

    /// Issue 3047 -- a probe runner cannot need the console's port, so the
    /// console opens first and sees the boot the flash's reset starts. The
    /// banner arrives while the flash still runs and is graded once it ends;
    /// `--timeout` (shorter than the flash here) counts from the flash's end.
    #[test]
    fn a_probe_flash_opens_the_console_first_and_grades_after_the_flash() {
        let d = tempfile::tempdir().unwrap();
        let r = fake_probe(d.path(), 0);
        let mut plan = flash_plan("/dev/ttyACM7");
        plan.target.flasher = Some("pyocd".into());
        let mut a = args();
        a.grade.expect = vec!["Booted: ready".into()];
        a.timeout = Some(0.5);
        assert_eq!(go(d.path(), &plan, &a, r), 0);
        assert!(
            d.path().join("saw-console").exists(),
            "the flash ran before the console was up"
        );
        let run = run_exec::run_dir(d.path(), "blinky");
        let console = std::fs::read_to_string(run.join("console.log")).unwrap();
        assert!(console.contains("Booted: ready"), "{console}");
        assert!(
            run.join("console-plan.json").exists(),
            "the console's plan has its own file"
        );
    }

    /// Issue 3047 -- with the console already open, a failed flash is still
    /// the verb's result, and the console is stopped.
    #[test]
    fn a_failed_probe_flash_is_its_own_exit_and_stops_the_console() {
        let d = tempfile::tempdir().unwrap();
        let r = fake_probe(d.path(), 2);
        let mut plan = flash_plan("/dev/ttyACM7");
        plan.target.flasher = Some("pyocd".into());
        let mut a = args();
        // Nothing grading could end: the console prints no such line and runs
        // ten minutes, so only the failed flash's stop ends this run.
        a.grade.expect = vec!["never printed".into()];
        a.timeout = Some(600.0);
        // Issue 3080 -- the proof is the console's process, not a duration: a
        // wall-clock bound could not tell a stopped console from a loaded host.
        // The hang guard is only that, far above any load and far below the
        // console's own ten minutes.
        let (tx, rx) = std::sync::mpsc::channel();
        let dir = d.path().to_path_buf();
        std::thread::spawn(move || {
            let _ = tx.send(go(&dir, &plan, &a, r));
        });
        let code = rx
            .recv_timeout(std::time::Duration::from_secs(120))
            .expect("the console was not stopped: the run is still waiting on it");
        assert_eq!(code, 2);
        let pid = std::fs::read_to_string(d.path().join("console-pid"))
            .expect("the console never started");
        assert!(
            !process_running(pid.trim()),
            "the console ({}) is still running after the failed flash",
            pid.trim()
        );
    }

    /// Whether `pid` is a live process: present in `/proc` and not a zombie.
    fn process_running(pid: &str) -> bool {
        std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
            !stat
                .rsplit(')')
                .next()
                .unwrap_or_default()
                .trim_start()
                .starts_with('Z')
        })
    }

    /// A console opened before a flash reports its timeout in the timeout's
    /// own frame: from the flash's end, not from when the console started.
    /// On the board a 10 s timeout after an 8.6 s flash read "timed out
    /// after 18.7 s".
    #[test]
    fn a_gated_console_times_out_in_the_timeouts_frame() {
        let _g = crate::target_session::tests::FLAG
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let d = tempfile::tempdir().unwrap();
        let r = fake_probe(d.path(), 0);
        let c = monitor_plan(&flash_plan("/dev/ttyACM7"));
        let mut a = args();
        a.grade.expect = vec!["never printed".into()];
        a.timeout = Some(0.5);
        let exec = a.console_exec();
        let x = Execution {
            ws: d.path(),
            nano_ros_root: None,
            exec: &exec,
            runner: Some(r),
        };
        let gate = run_exec::Gate::default();
        let report = std::thread::scope(|sc| {
            let h = sc.spawn(|| {
                run_exec::execute_report_gated(&c, &x, ConsoleSink::LogOnly, Some(&gate))
            });
            // The "flash" takes 1.5 s; the console is already up.
            std::thread::sleep(std::time::Duration::from_millis(1500));
            gate.open();
            h.join().unwrap()
        });
        assert_ne!(report.code, 0, "{}", report.detail);
        let secs: f64 = report
            .detail
            .split("after ")
            .nth(1)
            .and_then(|t| t.split(" s").next())
            .and_then(|t| t.parse().ok())
            .unwrap_or_else(|| panic!("no time in {:?}", report.detail));
        assert!(secs < 1.4, "counted the flash too: {}", report.detail);
    }

    /// A `west` flash takes its runner from the plan, else the build's
    /// `runners.yaml`; a `command` flash has none nros can see.
    #[test]
    fn the_flash_runner_is_the_plans_then_the_builds() {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("zephyr")).unwrap();
        std::fs::write(
            d.path().join("zephyr/runners.yaml"),
            "runners:\n- jlink\n- pyocd\nflash-runner: jlink\n",
        )
        .unwrap();
        let mut p = flash_plan("/dev/ttyACM7");
        p.target.flasher = Some("west".into());
        p.build_dir = Some(d.path().to_path_buf());
        assert_eq!(run_plan::flash_runner(&p).as_deref(), Some("jlink"));
        p.args.insert("runner".into(), "pyocd".into());
        assert_eq!(run_plan::flash_runner(&p).as_deref(), Some("pyocd"));
        p.target.flasher = Some("command".into());
        assert_eq!(run_plan::flash_runner(&p), None);
        p.target.flasher = Some("probe-rs".into());
        assert_eq!(run_plan::flash_runner(&p).as_deref(), Some("probe-rs"));
    }

    #[test]
    fn a_failed_flash_is_exit_two_and_opens_no_console() {
        let d = tempfile::tempdir().unwrap();
        let r = fake(d.path(), 2);
        assert_eq!(go(d.path(), &flash_plan("/dev/ttyACM7"), &args(), r), 2);
        assert!(!d.path().join("console-erased").exists());
    }

    #[test]
    fn a_prepare_step_needing_a_person_fails_under_no_prompt() {
        let d = tempfile::tempdir().unwrap();
        let r = fake(d.path(), 0);
        let mut p = flash_plan("/dev/ttyACM7");
        p.prepare.push(PrepareStep::Say(
            "Hold BOOTSEL, then plug the board in".into(),
        ));
        assert_eq!(go(d.path(), &p, &args(), r), 2);
        assert!(
            !d.path().join("flashed").exists(),
            "flashed after a failed prepare"
        );
    }

    #[test]
    fn the_console_plan_is_the_serial_runner_on_the_flash_port() {
        let mut f = flash_plan("/dev/ttyUSB3");
        f.args.insert("command".into(), "pyocd flash {elf}".into());
        let c = monitor_plan(&f);
        assert_eq!(c.verb, Verb::Console);
        assert_eq!(c.runner.name, "serial");
        assert_eq!(c.console.port.as_deref(), Some("/dev/ttyUSB3"));
        assert!(c.passthrough.is_empty());
        assert!(!c.args.contains_key("command"));
        assert!(c.validate().is_ok());
    }

    /// A dry run prints its plan when the port ladder cannot answer (a bench
    /// entry whose device is unplugged, or two matching devices). A real
    /// flash still stops on it, as RFC-0118 D2's exit 3.
    #[test]
    fn a_dry_run_keeps_its_plan_when_the_port_does_not_resolve() {
        let refused = || {
            Err(run_plan::ResolveError::Unresolved(
                "board `b` is recorded as serial 42, and no attached device has it".into(),
            ))
        };
        let (bench, note) = bench_or_note(refused(), true, Some("probe-7".into()))
            .expect("a dry run does not stop on the port");
        assert_eq!(bench.port, None);
        assert_eq!(bench.probe.as_deref(), Some("probe-7"));
        assert!(note.unwrap().contains("serial 42"));
        assert!(bench_or_note(refused(), false, None).is_err());
        let found = run_plan::Bench {
            port: Some("/dev/ttyACM0".into()),
            probe: None,
        };
        let (bench, note) = bench_or_note(Ok(found.clone()), true, None).unwrap();
        assert_eq!(bench, found);
        assert_eq!(note, None);
    }

    /// The dry run's text shows a serial console with no port as unresolved,
    /// with the reason, every line a TOML comment.
    #[test]
    fn the_dry_run_text_shows_an_unresolved_port() {
        let mut p = flash_plan("/dev/ttyACM0");
        assert_eq!(unresolved_port_line(&p, None), None);
        p.console.port = None;
        let line = unresolved_port_line(&p, Some("two devices match:\n  /dev/a\n  /dev/b"))
            .expect("no port on a serial console");
        assert!(line.starts_with("# console.port: unresolved"), "{line}");
        assert!(line.lines().all(|l| l.starts_with('#')), "{line}");
        assert!(line.contains("/dev/b"), "{line}");
        let default = unresolved_port_line(&p, None).unwrap();
        assert!(default.contains("--port"), "{default}");
        p.console.kind = ConsoleKind::Rtt;
        assert_eq!(unresolved_port_line(&p, None), None);
    }
}
