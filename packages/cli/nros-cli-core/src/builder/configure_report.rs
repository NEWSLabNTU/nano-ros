//! Issue 3137 — a failed `cmake` configure ends on the error that caused it.
//!
//! A toolchain file that refuses writes one good `message(FATAL_ERROR)` block,
//! and CMake then keeps going: "unable to find a build program", "CMAKE_C_COMPILER
//! not set", "Configuring incomplete". Those follow-on errors name tools that are
//! not the problem, and when nros streamed the configure straight through and
//! closed on the whole configure command, the one message that said what to do
//! sat in the middle of the noise.
//!
//! So the configure's output is read line by line. Everything up to the first
//! `CMake Error` prints as it arrives, so a long configure still shows its
//! progress. The first error block prints too. After it, nothing more is shown:
//! the rest goes to a log file in the build directory, which the final line
//! names, together with `-v`. Under `-v` the configure is not captured at all.

use std::{
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    sync::mpsc,
};

/// The log a failed configure's full output is written to, in its build dir.
pub const CONFIGURE_LOG: &str = "nros-configure.log";

/// What a configure run produced, for the caller's error message.
pub struct Report {
    pub status: ExitStatus,
    /// Whether a `CMake Error` block was seen (and printed).
    pub error_shown: bool,
    /// Where the full transcript went, when the run failed and it could be
    /// written.
    pub log: Option<PathBuf>,
}

impl Report {
    /// The reason a failed configure reports, in words: never the command.
    #[must_use]
    pub fn failure_reason(&self, verbose: bool) -> String {
        let what = if self.error_shown {
            "CMake stopped at the error above"
        } else {
            "CMake exited without naming an error"
        };
        if verbose {
            return format!("{what} ({})", self.status);
        }
        match &self.log {
            Some(log) => format!(
                "{what}; its follow-on errors and the configure command are in {} \
                 (or rerun with -v)",
                log.display()
            ),
            None => format!("{what}; rerun with -v for the configure command and its full output"),
        }
    }
}

/// Where a line sits relative to the first error block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// Before any `CMake Error`: lines print as they arrive.
    Before,
    /// Inside the first error block: lines print.
    InBlock,
    /// After the first block: lines are only logged.
    After,
}

fn starts_error(line: &str) -> bool {
    line.starts_with("CMake Error")
}

/// Whether `line` continues the error block that is open: its indented
/// message, the call stack, and the blank lines between them.
fn continues_block(line: &str) -> bool {
    line.is_empty() || line.starts_with(char::is_whitespace) || line.starts_with("Call Stack")
}

/// The phase after `line`, given the phase before it.
fn step(phase: Phase, line: &str) -> Phase {
    match phase {
        Phase::Before if starts_error(line) => Phase::InBlock,
        Phase::Before => Phase::Before,
        Phase::InBlock if continues_block(line) => Phase::InBlock,
        Phase::InBlock | Phase::After => Phase::After,
    }
}

#[derive(Clone, Copy)]
enum Stream {
    Out,
    Err,
}

/// Runs a configure command. Under `verbose` its output passes straight
/// through; otherwise it is shown up to and including the first `CMake Error`
/// block, and on failure the whole transcript (headed by `display`, the
/// command) is written to `log_dir/nros-configure.log`.
pub fn run(
    mut cmd: Command,
    display: &str,
    log_dir: Option<&Path>,
    verbose: bool,
) -> std::io::Result<Report> {
    if verbose {
        let status = cmd.status()?;
        return Ok(Report {
            status,
            error_shown: false,
            log: None,
        });
    }
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let (tx, rx) = mpsc::channel::<(Stream, String)>();
    let mut readers = Vec::new();
    if let Some(out) = child.stdout.take() {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            for line in BufReader::new(out).lines().map_while(Result::ok) {
                let _ = tx.send((Stream::Out, line));
            }
        }));
    }
    if let Some(err) = child.stderr.take() {
        let tx = tx.clone();
        readers.push(std::thread::spawn(move || {
            for line in BufReader::new(err).lines().map_while(Result::ok) {
                let _ = tx.send((Stream::Err, line));
            }
        }));
    }
    drop(tx);

    let mut transcript = Vec::new();
    let mut phase = Phase::Before;
    let mut held = Vec::new();
    for (stream, line) in rx {
        phase = step(phase, &line);
        transcript.push(line.clone());
        match phase {
            Phase::Before | Phase::InBlock => emit(stream, &line),
            Phase::After => held.push((stream, line)),
        }
    }
    for r in readers {
        let _ = r.join();
    }
    let status = child.wait()?;
    let error_shown = phase != Phase::Before;
    if status.success() {
        // A configure that succeeds after an error block (an error CMake
        // reported and still let the configure finish) hides nothing: print
        // what was held.
        for (stream, line) in held {
            emit(stream, &line);
        }
        return Ok(Report {
            status,
            error_shown,
            log: None,
        });
    }
    let log = log_dir.and_then(|dir| write_log(dir, display, &transcript));
    Ok(Report {
        status,
        error_shown,
        log,
    })
}

fn emit(stream: Stream, line: &str) {
    match stream {
        Stream::Out => {
            let mut o = std::io::stdout().lock();
            let _ = writeln!(o, "{line}");
        }
        Stream::Err => {
            let mut e = std::io::stderr().lock();
            let _ = writeln!(e, "{line}");
        }
    }
}

fn write_log(dir: &Path, display: &str, transcript: &[String]) -> Option<PathBuf> {
    std::fs::create_dir_all(dir).ok()?;
    let path = dir.join(CONFIGURE_LOG);
    let mut text = format!("# configure command:\n# {display}\n\n");
    for l in transcript {
        text.push_str(l);
        text.push('\n');
    }
    std::fs::write(&path, text).ok()?;
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The transcript issue 3137 recorded, shortened: one toolchain refusal,
    /// then CMake's follow-on errors.
    const SEEN: &str = "\
-- The C compiler identification is unknown
CMake Error at toolchain/arm-freertos-tiarmclang-cr5f.cmake:26 (message):
  arm-freertos-tiarmclang-cr5f: TI_ARM_CLANG_ROOT does not name a TI Arm
  Clang install.  Install it from TI, then set TI_ARM_CLANG_ROOT.
Call Stack (most recent call first):
  /usr/share/cmake-3.22/Modules/CMakeDetermineSystem.cmake:124 (include)
  CMakeLists.txt:24 (project)


CMake Error: CMake was unable to find a build program corresponding to \"Unix Makefiles\".
CMake Error: CMAKE_C_COMPILER not set, after EnableLanguage
CMake Error: CMAKE_CXX_COMPILER not set, after EnableLanguage
-- Configuring incomplete, errors occurred!
";

    fn phases(text: &str) -> Vec<(Phase, &str)> {
        let mut p = Phase::Before;
        text.lines()
            .map(|l| {
                p = step(p, l);
                (p, l)
            })
            .collect()
    }

    #[test]
    fn the_first_error_block_shows_and_its_follow_on_errors_do_not() {
        let shown: Vec<&str> = phases(SEEN)
            .into_iter()
            .filter(|(p, _)| *p != Phase::After)
            .map(|(_, l)| l)
            .collect();
        let shown = shown.join("\n");
        assert!(
            shown.contains("-- The C compiler identification"),
            "progress before the error shows"
        );
        assert!(
            shown.contains("TI_ARM_CLANG_ROOT does not name"),
            "the refusal shows"
        );
        assert!(
            shown.contains("CMakeLists.txt:24 (project)"),
            "its call stack shows"
        );
        assert!(
            !shown.contains("CMAKE_C_COMPILER not set"),
            "a follow-on error is held"
        );
        assert!(
            !shown.contains("unable to find a build program"),
            "a follow-on error is held"
        );
        assert!(
            !shown.contains("Configuring incomplete"),
            "CMake's summary is held"
        );
    }

    #[test]
    fn a_clean_configure_shows_everything() {
        let text =
            "-- Configuring done\n-- Generating done\n-- Build files have been written to: /x\n";
        assert!(phases(text).iter().all(|(p, _)| *p == Phase::Before));
    }

    #[cfg(unix)]
    #[test]
    fn a_failed_run_logs_everything_and_names_the_log_not_the_command() {
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("seen.txt");
        std::fs::write(&script, SEEN).unwrap();
        let mut cmd = Command::new("sh");
        cmd.arg("-c")
            .arg(format!("cat '{}' >&2; exit 1", script.display()));
        let display = "cmake -S src -B build -DNROS_SECRET_FLAG=1";
        let r = run(cmd, display, Some(dir.path()), false).unwrap();
        assert!(!r.status.success());
        assert!(r.error_shown);
        let log = r.log.clone().expect("a failed configure writes its log");
        let text = std::fs::read_to_string(&log).unwrap();
        assert!(text.contains(display), "the log holds the command");
        assert!(
            text.contains("CMAKE_C_COMPILER not set"),
            "the log holds the follow-on errors"
        );
        let reason = r.failure_reason(false);
        assert!(reason.contains("the error above"), "{reason}");
        assert!(reason.contains(CONFIGURE_LOG), "{reason}");
        assert!(
            !reason.contains("-DNROS_SECRET_FLAG"),
            "the reason never carries the command: {reason}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_successful_run_writes_no_log() {
        let dir = tempfile::tempdir().unwrap();
        let mut cmd = Command::new("sh");
        cmd.arg("-c").arg("echo '-- Configuring done'");
        let r = run(cmd, "cmake", Some(dir.path()), false).unwrap();
        assert!(r.status.success());
        assert!(!r.error_shown);
        assert!(r.log.is_none());
        assert!(!dir.path().join(CONFIGURE_LOG).exists());
    }
}
