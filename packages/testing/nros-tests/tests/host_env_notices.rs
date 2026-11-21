//! Phase-581 W14 (RFC-0140 D9, D11, Decision 5) -- what a `linux` image does
//! with the variables it does not read, the one it refuses, and rcutils'
//! console variables.
//!
//! The image (`bins/env-notice-probe-c`, row `env-notice-probe-c`, an owned
//! entry on the bringup road) is a C hand `main` that opens TWO sessions in
//! one process, logs one WARN line through the C logger and exits. Each
//! session open resolves the boot config (core's startup sweep) and opens a
//! zenoh session (the zenoh package's sweep), so a notice that is not once
//! per process shows up twice.
//!
//! The rows are read from the registry (`knobs.toml`, the zenoh package's
//! `nros-knobs.toml`), each notice is compared with its row's `help`, and every
//! run starts from an environment with every row of the registry removed: the
//! test shell is usually a sourced ROS one (`ROS_LOCALHOST_ONLY=0`), and a
//! notice it caused would be counted against the row under test.
//!
//! A router is started so both sessions open (an absent one is an unmet
//! precondition); no line read here depends on traffic. Each run is in its
//! own temp dir.

use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

use nros_tests::{
    fixtures::{self, RequireFixture, Rmw},
    output, project_root,
};

const LEAF: &str = "packages/testing/nros-tests/bins/env-notice-probe-c";
const BOOT: Duration = Duration::from_secs(30);

/// One `[[env]]` row of the registry.
#[derive(Debug, Clone)]
struct Row {
    name: String,
    disposition: String,
    stated: Option<String>,
    refuse_if: Option<String>,
    instead: Option<String>,
    /// Stock ROS 2's own default values: set to one, the row is not noticed.
    silent: Vec<String>,
    help: String,
}

fn rows_of(rel: &str) -> Vec<Row> {
    let path = project_root().join(rel);
    let text =
        std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let v: toml::Table =
        toml::from_str(&text).unwrap_or_else(|e| panic!("parse {}: {e}", path.display()));
    let s = |r: &toml::Value, k: &str| r.get(k).and_then(|x| x.as_str()).map(str::to_string);
    v["env"]
        .as_array()
        .expect("[[env]] rows")
        .iter()
        .filter(|r| r.get("pattern").and_then(|p| p.as_bool()) != Some(true))
        .map(|r| Row {
            // A nano-ros row is spelled by its key (`census.out` is
            // `NROS_CENSUS_OUT`, RFC-0140 D3); a foreign one by its name.
            name: s(r, "name").unwrap_or_else(|| {
                let key = s(r, "key").expect("a name or a key");
                format!("NROS_{}", key.to_uppercase().replace('.', "_"))
            }),
            disposition: s(r, "disposition").expect("a disposition"),
            stated: s(r, "stated"),
            refuse_if: s(r, "refuse_if"),
            instead: s(r, "instead"),
            silent: r
                .get("silent")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .filter_map(|v| v.as_str().map(str::to_string))
                        .collect()
                })
                .unwrap_or_default(),
            help: s(r, "help").unwrap_or_default().trim().to_string(),
        })
        .collect()
}

/// Core's rows and the zenoh package's: every row an image on this road reads.
fn registry() -> Vec<Row> {
    let mut rows = rows_of("packages/tooling/nros-zephyr-build/knobs.toml");
    rows.extend(rows_of("packages/rmw/zenoh/nros-rmw-zenoh/nros-knobs.toml"));
    rows
}

fn row<'a>(rows: &'a [Row], name: &str) -> &'a Row {
    rows.iter()
        .find(|r| r.name == name)
        .unwrap_or_else(|| panic!("no `{name}` row in the registry"))
}

fn probe() -> PathBuf {
    fixtures::build_cmake_leaf_rmw(LEAF, "env_notice_probe_c", Rmw::Zenoh)
        .require("prebuilt env-notice-probe-c")
}

/// What one run printed.
struct Run {
    stdout: String,
    stderr: String,
}

impl Run {
    fn lines(&self) -> impl Iterator<Item = &str> {
        self.stdout.lines().chain(self.stderr.lines())
    }
    fn count(&self, marker: &str) -> usize {
        self.lines().filter(|l| l.contains(marker)).count()
    }
    fn both_sessions_opened(&self) -> bool {
        self.stdout
            .lines()
            .any(|l| l.trim() == output::ENV_NOTICE_PROBE_SESSIONS)
    }
    fn show(&self) -> String {
        format!("--- stdout\n{}--- stderr\n{}", self.stdout, self.stderr)
    }
}

/// Run the probe against `locator` with every registry row removed, then
/// `env` set, in a temp dir; kill it after [`BOOT`].
fn run(bin: &Path, rows: &[Row], locator: &str, env: &[(&str, &str)]) -> Run {
    let dir = tempfile::tempdir().expect("tempdir");
    let mut cmd = Command::new(bin);
    cmd.current_dir(dir.path())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for r in rows {
        cmd.env_remove(&r.name);
    }
    for v in ["ROS_DOMAIN_ID", "NROS_RMW", "NROS_SESSION_MODE"] {
        cmd.env_remove(v);
    }
    cmd.env("NROS_LOCATOR", locator);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let mut child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("spawn {}: {e}", bin.display()));
    let mut out = child.stdout.take().expect("stdout");
    let mut err = child.stderr.take().expect("stderr");
    let readers = (
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = out.read_to_string(&mut s);
            s
        }),
        std::thread::spawn(move || {
            let mut s = String::new();
            let _ = err.read_to_string(&mut s);
            s
        }),
    );
    let start = Instant::now();
    loop {
        if child.try_wait().expect("wait").is_some() {
            break;
        }
        if start.elapsed() > BOOT {
            let _ = child.kill();
            let _ = child.wait();
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    Run {
        stdout: readers.0.join().unwrap_or_default(),
        stderr: readers.1.join().unwrap_or_default(),
    }
}

/// The notice line an IGNORE row prints: `<VAR> is set, but nano-ros does not
/// read it: <help>`.
fn notice(r: &Row) -> String {
    format!("{}{}{}", r.name, output::ENV_NOT_READ, r.help)
}

/// Per IGNORE row (and the security row while its condition does not hold):
/// set, the image notices it exactly once over two sessions, says nothing
/// else, and boots.
#[test]
fn each_ignored_variable_is_noticed_once_per_process_over_two_sessions() {
    let rows = registry();
    let bin = probe();
    let router = fixtures::or_unmet(fixtures::ZenohRouter::start_unique());
    let locator = router.locator();

    // The premise: a run with nothing set notices nothing.
    let quiet = run(&bin, &rows, &locator, &[]);
    assert!(
        quiet.both_sessions_opened(),
        "the probe did not open two sessions\n{}",
        quiet.show()
    );
    assert_eq!(quiet.count(output::ENV_NOT_READ), 0, "{}", quiet.show());

    // Every IGNORE row not compared with a statement (RMW_IMPLEMENTATION is
    // compared with the image's backend, below).
    let mut cases: Vec<(&Row, &str)> = rows
        .iter()
        .filter(|r| r.disposition == "ignore" && r.stated.is_none())
        .map(|r| (r, "1"))
        .collect();
    assert!(
        cases.len() >= 13,
        "the premise: D9's IGNORE rows (discovery, namespace, log dir, home, two \
         RCUTILS_*, loans, router config, three security): {cases:?}"
    );
    // Non-enforced security: ROS_SECURITY_ENABLE=true without Enforce.
    cases.push((row(&rows, "ROS_SECURITY_ENABLE"), "true"));

    for (r, value) in cases {
        let got = run(&bin, &rows, &locator, &[(r.name.as_str(), value)]);
        let want = notice(r);
        let found = got.lines().filter(|l| l.ends_with(&want)).count();
        let any = got.count(output::ENV_NOT_READ);
        // The record docs/roadmap/data/phase-581-w14-measure.md quotes.
        eprintln!(
            "{}={value}: notice={found} notices={any} sessions={}",
            r.name,
            u8::from(got.both_sessions_opened()) * 2
        );
        assert_eq!(found, 1, "{}: want {want:?} once\n{}", r.name, got.show());
        assert_eq!(
            any,
            1,
            "{}: one notice and no other\n{}",
            r.name,
            got.show()
        );
        assert!(
            got.both_sessions_opened(),
            "{}: an ignored variable must not stop the boot\n{}",
            r.name,
            got.show()
        );
    }

    // A row's stock-ROS default value (a sourced Humble shell's
    // `ROS_LOCALHOST_ONLY=0`) changes nothing in stock ROS either, so it is
    // not noticed.
    let silent: Vec<(&Row, &str)> = rows
        .iter()
        .flat_map(|r| r.silent.iter().map(move |v| (r, v.as_str())))
        .collect();
    assert!(
        silent
            .iter()
            .any(|(r, v)| r.name == "ROS_LOCALHOST_ONLY" && *v == "0"),
        "the premise: ROS_LOCALHOST_ONLY=0 is a silent value: {silent:?}"
    );
    for (r, value) in silent {
        let got = run(&bin, &rows, &locator, &[(r.name.as_str(), value)]);
        let any = got.count(output::ENV_NOT_READ);
        eprintln!("{}={value} (stock default): notices={any}", r.name);
        assert_eq!(any, 0, "{}={value}: not noticed\n{}", r.name, got.show());
        assert!(got.both_sessions_opened(), "{}\n{}", r.name, got.show());
    }
    drop(router);
}

/// `RMW_IMPLEMENTATION` naming the image's own backend says nothing; naming
/// another backend, or a library nano-ros has no backend for, is noticed once.
#[test]
fn rmw_implementation_is_noticed_only_when_it_names_another_backend() {
    let rows = registry();
    assert_eq!(
        row(&rows, "RMW_IMPLEMENTATION").stated.as_deref(),
        Some("rmw"),
        "the premise: compared with the image's backend, not swept"
    );
    let bin = probe();
    let router = fixtures::or_unmet(fixtures::ZenohRouter::start_unique());
    let locator = router.locator();
    for (value, noticed) in [
        ("rmw_zenoh_cpp", false),
        ("rmw_cyclonedds_cpp", true),
        ("rmw_fastrtps_cpp", true),
    ] {
        let got = run(&bin, &rows, &locator, &[("RMW_IMPLEMENTATION", value)]);
        let want = format!(
            "RMW_IMPLEMENTATION={value}{}zenoh",
            output::ENV_RMW_IMPLEMENTATION_NOT_READ
        );
        let found = got.count(&want);
        let any = got.count(output::ENV_NOT_READ);
        eprintln!("RMW_IMPLEMENTATION={value}: notice={found} notices={any}");
        assert_eq!(
            found,
            usize::from(noticed),
            "{value}: want {want:?}\n{}",
            got.show()
        );
        assert_eq!(any, usize::from(noticed), "{value}\n{}", got.show());
        assert!(got.both_sessions_opened(), "{value}\n{}", got.show());
    }
    drop(router);
}

/// Enforced security (`ROS_SECURITY_ENABLE=true` with
/// `ROS_SECURITY_STRATEGY=Enforce`) refuses the boot, naming the row and what
/// to do instead, once, before any session opens.
#[test]
fn enforced_security_refuses_the_boot_naming_the_row_and_what_to_do() {
    let rows = registry();
    let sec = row(&rows, "ROS_SECURITY_ENABLE");
    assert_eq!(sec.disposition, "refuse");
    assert_eq!(
        sec.refuse_if.as_deref(),
        Some("ROS_SECURITY_ENABLE=true && ROS_SECURITY_STRATEGY=Enforce")
    );
    let instead = sec.instead.as_deref().expect("what to do instead");
    let bin = probe();
    let router = fixtures::or_unmet(fixtures::ZenohRouter::start_unique());
    let got = run(
        &bin,
        &rows,
        &router.locator(),
        &[
            ("ROS_SECURITY_ENABLE", "true"),
            ("ROS_SECURITY_STRATEGY", "Enforce"),
        ],
    );
    let want = format!("ROS_SECURITY_ENABLE{}{instead}", output::ENV_REFUSED);
    let refused = got.count(&want);
    let session_refused = got.count(&format!("{}1 refused", output::ENV_NOTICE_PROBE_REFUSED));
    eprintln!("enforced security: refused={refused} session 1 refused={session_refused}");
    assert_eq!(refused, 1, "want {want:?} once\n{}", got.show());
    assert_eq!(session_refused, 1, "{}", got.show());
    assert!(!got.both_sessions_opened(), "{}", got.show());
    drop(router);
}

/// rcutils' console variables shape the C image's console lines: the format
/// replaces the sink's layout, colour wraps each line in its severity's
/// colour, and `0` turns colour off.
#[test]
fn a_c_image_console_follows_rcutils_format_and_colour() {
    let rows = registry();
    for name in ["RCUTILS_CONSOLE_OUTPUT_FORMAT", "RCUTILS_COLORIZED_OUTPUT"] {
        assert_eq!(row(&rows, name).disposition, "respect", "{name}");
    }
    let bin = probe();
    let router = fixtures::or_unmet(fixtures::ZenohRouter::start_unique());
    let locator = router.locator();
    let msg = output::ENV_NOTICE_PROBE_LOG_MESSAGE;
    let line_of = |got: &Run| -> Option<String> {
        got.stderr
            .lines()
            .find(|l| l.contains(msg))
            .map(str::to_string)
    };

    // Unset: the sink's own layout, `[WARN] <logger>: [<stamp>] <message>`.
    let plain = run(&bin, &rows, &locator, &[]);
    let line = line_of(&plain).unwrap_or_else(|| panic!("no log line\n{}", plain.show()));
    assert!(
        line.starts_with("[WARN] env_notice_probe: ") && line.ends_with(msg),
        "{line:?}"
    );

    let format = ("RCUTILS_CONSOLE_OUTPUT_FORMAT", "[{severity}] {message}");
    let got = run(&bin, &rows, &locator, &[format]);
    let line = line_of(&got).unwrap_or_else(|| panic!("no log line\n{}", got.show()));
    eprintln!("format: {line:?}");
    assert_eq!(line, format!("[WARN] {msg}"), "{}", got.show());
    assert!(
        !got.stderr.contains('\x1b'),
        "no colour unless asked\n{}",
        got.show()
    );

    let got = run(
        &bin,
        &rows,
        &locator,
        &[format, ("RCUTILS_COLORIZED_OUTPUT", "1")],
    );
    let line = line_of(&got).unwrap_or_else(|| panic!("no log line\n{}", got.show()));
    eprintln!("format + colour: {line:?}");
    assert_eq!(
        line,
        format!("\x1b[33m[WARN] {msg}\x1b[0m"),
        "{}",
        got.show()
    );

    // `{time}` is the wall clock, seconds since the UNIX epoch with nine
    // digits of fraction, as rcutils prints it.
    let got = run(
        &bin,
        &rows,
        &locator,
        &[("RCUTILS_CONSOLE_OUTPUT_FORMAT", "{time} {message}")],
    );
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("a clock after the epoch")
        .as_secs_f64();
    let line = line_of(&got).unwrap_or_else(|| panic!("no log line\n{}", got.show()));
    eprintln!("time: {line:?}");
    let stamp = line
        .strip_suffix(&format!(" {msg}"))
        .unwrap_or_else(|| panic!("{line:?}"));
    let (secs, frac) = stamp.split_once('.').unwrap_or_else(|| panic!("{line:?}"));
    assert_eq!(frac.len(), 9, "{line:?}");
    let t: f64 = stamp.parse().unwrap_or_else(|e| panic!("{line:?}: {e}"));
    assert!(
        (now - t).abs() < 120.0,
        "{line:?}: {secs} s is not the wall clock ({now})"
    );

    let got = run(&bin, &rows, &locator, &[("RCUTILS_COLORIZED_OUTPUT", "0")]);
    let line = line_of(&got).unwrap_or_else(|| panic!("no log line\n{}", got.show()));
    eprintln!("colour off: {line:?}");
    assert!(!got.stderr.contains('\x1b'), "{}", got.show());
    assert!(line.starts_with("[WARN] env_notice_probe: "), "{line:?}");

    // The variables are read, so neither is noticed.
    assert_eq!(got.count(output::ENV_NOT_READ), 0, "{}", got.show());
    drop(router);
}
