//! Issue #6096 -- the post-build verbs of `nros image`: `check --knobs`,
//! `check --priority-plan`, `boot-report` and `violations`.
//!
//! Each runs a checker or decoder the SDK root ships under `scripts/` (an
//! installed toolchain's `share/nano-ros/scripts/`, or a checkout's
//! `scripts/`), found by the ladder `nros sdk-root` prints
//! ([`crate::orchestration::nano_ros_root`]). The toolchain answering is the
//! one the project pins, so the decoder is the one that matches the image's
//! record layout. The scripts' text and exit codes are passed through
//! unchanged: the verb is the interface, the script path is not.
//!
//! Not a Rust port: the four carry their own self-tests, which the tree's
//! gates run, and a second copy of each wire format would drift from the
//! first.

use std::{
    ffi::OsString,
    path::{Path, PathBuf},
};

use clap::Args as ClapArgs;
use eyre::Result;

/// The knob-delivery checker: every resolved knob reached the compile.
pub const KNOBS_SCRIPT: &str = "check-knob-delivery.py";
/// The derived-priority-plan checker, run in its `--derived-plan` mode.
pub const PRIORITY_PLAN_SCRIPT: &str = "check-sched-task-priority-plan-image.py";
/// The boot-report (and payload-class record) decoder.
pub const BOOT_REPORT_SCRIPT: &str = "read-boot-report.py";
/// The contract-violation record decoder.
pub const VIOLATIONS_SCRIPT: &str = "read-violation-record.py";

/// The record `nros dev codegen entry` writes beside the generated entry.
pub const PRIORITY_RECORD: &str = crate::codegen::entry::priority_record::RECORD_JSON;
/// The suffix of the entry TU `codegen entry` generates for a C/C++ image.
pub const ENTRY_TU_SUFFIX: &str = "_nros_main_generated.cpp";

#[derive(Debug, ClapArgs)]
pub struct BootReportArgs {
    /// The linked image the target is running (its symbol table names the
    /// record's address and size).
    pub elf: PathBuf,
    /// The record's bytes, dumped from the target (`savemem`, `pmemsave`,
    /// `sysbus ReadBytes`).
    #[arg(required_unless_present = "addr_only")]
    pub dump: Option<PathBuf>,
    /// Print `<ADDR> <LEN>` for the dump command, and stop.
    #[arg(long)]
    pub addr_only: bool,
    /// Decode the subscriber payload-class record instead of the boot report.
    #[arg(long)]
    pub alloc: bool,
}

#[derive(Debug, ClapArgs)]
pub struct ViolationsArgs {
    /// The linked image the target is running (its symbol table names the
    /// record, its rodata the endpoint names).
    pub elf: PathBuf,
    /// The record's bytes, dumped from the target.
    #[arg(required_unless_present = "addr_only")]
    pub dump: Option<PathBuf>,
    /// Print `<ADDR> <LEN>` for the dump command, and stop.
    #[arg(long)]
    pub addr_only: bool,
    /// Print the record as one JSON object (schema
    /// `nros.image.violations.v1`): the header, then the stored violations
    /// newest first.
    #[arg(long, conflicts_with = "addr_only")]
    pub json: bool,
}

/// The SDK root's `scripts/<name>`, or why there is none.
pub fn sdk_script(name: &str) -> std::result::Result<PathBuf, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("no current directory: {e}"))?;
    let Some(root) = crate::orchestration::nano_ros_root::resolve(None, &cwd) else {
        return Err(crate::orchestration::nano_ros_root::not_found_help());
    };
    script_in(&root, name)
}

/// `<root>/scripts/<name>`, refused when the root does not ship it.
pub fn script_in(root: &Path, name: &str) -> std::result::Result<PathBuf, String> {
    let p = root.join("scripts").join(name);
    if p.is_file() {
        Ok(p)
    } else {
        Err(format!(
            "the nano-ros SDK root {} ships no scripts/{name}, which this command runs. \
             The SDK root is older than this nros: install the matching toolchain with \
             `nros setup`",
            root.display()
        ))
    }
}

/// Run `python3 <script> <args>` and return its exit code. A run that
/// could not start, or was killed by a signal, is `cannot` (never a pass).
fn run_python(script: &Path, args: &[OsString], cannot: i32) -> i32 {
    match std::process::Command::new("python3")
        .arg(script)
        .args(args)
        .status()
    {
        Ok(st) => st.code().unwrap_or(cannot),
        Err(e) => {
            eprintln!("nros image: cannot run python3 {}: {e}", script.display());
            cannot
        }
    }
}

/// The arguments the knob-delivery checker takes for build dir `b`.
pub fn knobs_args(b: &Path) -> Vec<OsString> {
    vec![b.as_os_str().to_os_string()]
}

/// The `--derived-plan` arguments for build dir `b`: the record, the
/// image's `.config`, and the generated entry TU when there is exactly one.
/// `Err` names the input that is missing.
pub fn priority_plan_args(b: &Path) -> std::result::Result<Vec<OsString>, String> {
    let record = b.join(PRIORITY_RECORD);
    if !record.is_file() {
        return Err(format!(
            "{} does not exist: the image's entry was not generated by `nros dev codegen \
             entry`, so it records no priority plan",
            record.display()
        ));
    }
    let dotconfig = b.join("zephyr").join(".config");
    if !dotconfig.is_file() {
        return Err(format!(
            "{} does not exist: the priority-plan check resolves the bands from a Zephyr \
             image's .config, and {} is not a configured west build",
            dotconfig.display(),
            b.display()
        ));
    }
    let mut tus: Vec<PathBuf> = std::fs::read_dir(b)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.ends_with(ENTRY_TU_SUFFIX))
        })
        .collect();
    tus.sort();
    if tus.len() > 1 {
        return Err(format!(
            "{} holds {} generated entries ({}), so which one the record describes is \
             ambiguous",
            b.display(),
            tus.len(),
            tus.iter()
                .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    let mut a: Vec<OsString> = vec![
        "--derived-plan".into(),
        record.into_os_string(),
        dotconfig.into_os_string(),
    ];
    if let Some(tu) = tus.pop() {
        a.push(tu.into_os_string());
    }
    Ok(a)
}

/// Run the knob-delivery or priority-plan check on build dir `b`; returns
/// the exit code (0 pass, 1 fail, [`super::image_verb::CANNOT_CHECK`]).
pub fn check_build_dir(b: &Path, priority_plan: bool) -> i32 {
    use super::image_verb::CANNOT_CHECK;
    let cannot = |why: &str| {
        eprintln!("nros image check: cannot check: {why}");
        CANNOT_CHECK
    };
    if !b.is_dir() {
        return cannot(&format!("{} is not a directory", b.display()));
    }
    let (name, args) = if priority_plan {
        match priority_plan_args(b) {
            Ok(a) => (PRIORITY_PLAN_SCRIPT, a),
            Err(e) => return cannot(&e),
        }
    } else {
        (KNOBS_SCRIPT, knobs_args(b))
    };
    match sdk_script(name) {
        Ok(s) => run_python(&s, &args, CANNOT_CHECK),
        Err(e) => cannot(&e),
    }
}

/// The decoder's arguments for `nros image boot-report`.
pub fn boot_report_args(a: &BootReportArgs) -> Vec<OsString> {
    let mut v: Vec<OsString> = Vec::new();
    if a.alloc {
        v.push("--alloc".into());
    }
    if a.addr_only {
        v.push("--addr-only".into());
    }
    v.push(a.elf.clone().into_os_string());
    if !a.addr_only {
        if let Some(d) = &a.dump {
            v.push(d.clone().into_os_string());
        }
    }
    v
}

/// The decoder's arguments for `nros image violations`.
pub fn violations_args(a: &ViolationsArgs) -> Vec<OsString> {
    let mut v: Vec<OsString> = Vec::new();
    if a.addr_only {
        v.push("--addr-only".into());
    }
    if a.json {
        v.push("--json".into());
    }
    v.push(a.elf.clone().into_os_string());
    if !a.addr_only {
        if let Some(d) = &a.dump {
            v.push(d.clone().into_os_string());
        }
    }
    v
}

/// The exit code of a decode that could not run.
pub const CANNOT_DECODE: i32 = 2;

fn decode(verb: &str, script: &str, elf: &Path, args: Vec<OsString>) -> Result<()> {
    if !elf.is_file() {
        eprintln!("nros image {verb}: {}: not a file", elf.display());
        std::process::exit(CANNOT_DECODE);
    }
    let s = sdk_script(script).unwrap_or_else(|e| {
        eprintln!("nros image {verb}: {e}");
        std::process::exit(CANNOT_DECODE)
    });
    let code = run_python(&s, &args, CANNOT_DECODE);
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

pub fn boot_report(a: BootReportArgs) -> Result<()> {
    decode(
        "boot-report",
        BOOT_REPORT_SCRIPT,
        &a.elf,
        boot_report_args(&a),
    )
}

pub fn violations(a: ViolationsArgs) -> Result<()> {
    decode("violations", VIOLATIONS_SCRIPT, &a.elf, violations_args(&a))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(v: &[&str]) -> Vec<OsString> {
        v.iter().map(OsString::from).collect()
    }

    #[test]
    fn the_priority_plan_check_reads_the_record_the_config_and_the_one_entry() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        std::fs::create_dir_all(b.join("zephyr")).unwrap();
        std::fs::write(b.join(PRIORITY_RECORD), "{}").unwrap();
        std::fs::write(b.join("zephyr/.config"), "").unwrap();
        std::fs::write(b.join("zephyr_entry_nros_main_generated.cpp"), "").unwrap();
        let a = priority_plan_args(b).unwrap();
        assert_eq!(a[0], "--derived-plan");
        assert_eq!(a[1], b.join(PRIORITY_RECORD));
        assert_eq!(a[2], b.join("zephyr/.config"));
        assert_eq!(a[3], b.join("zephyr_entry_nros_main_generated.cpp"));
        assert_eq!(a.len(), 4);
    }

    #[test]
    fn a_build_with_no_generated_entry_is_checked_on_its_bands_alone() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        std::fs::create_dir_all(b.join("zephyr")).unwrap();
        std::fs::write(b.join(PRIORITY_RECORD), "{}").unwrap();
        std::fs::write(b.join("zephyr/.config"), "").unwrap();
        assert_eq!(priority_plan_args(b).unwrap().len(), 3);
    }

    #[test]
    fn a_missing_record_or_config_or_two_entries_cannot_be_checked() {
        let t = tempfile::tempdir().unwrap();
        let b = t.path();
        let e = priority_plan_args(b).unwrap_err();
        assert!(e.contains(PRIORITY_RECORD), "{e}");
        std::fs::write(b.join(PRIORITY_RECORD), "{}").unwrap();
        let e = priority_plan_args(b).unwrap_err();
        assert!(e.contains(".config"), "{e}");
        std::fs::create_dir_all(b.join("zephyr")).unwrap();
        std::fs::write(b.join("zephyr/.config"), "").unwrap();
        std::fs::write(b.join("a_nros_main_generated.cpp"), "").unwrap();
        std::fs::write(b.join("b_nros_main_generated.cpp"), "").unwrap();
        let e = priority_plan_args(b).unwrap_err();
        assert!(e.contains("2 generated entries"), "{e}");
    }

    #[test]
    fn a_build_dir_that_does_not_exist_cannot_be_checked() {
        let t = tempfile::tempdir().unwrap();
        let code = check_build_dir(&t.path().join("nope"), false);
        assert_eq!(code, super::super::image_verb::CANNOT_CHECK);
    }

    #[test]
    fn the_decoders_get_the_flags_their_scripts_take() {
        let a = BootReportArgs {
            elf: "z.elf".into(),
            dump: None,
            addr_only: true,
            alloc: false,
        };
        assert_eq!(boot_report_args(&a), os(&["--addr-only", "z.elf"]));
        let a = BootReportArgs {
            elf: "z.elf".into(),
            dump: Some("d.bin".into()),
            addr_only: false,
            alloc: true,
        };
        assert_eq!(boot_report_args(&a), os(&["--alloc", "z.elf", "d.bin"]));
        let a = ViolationsArgs {
            elf: "z.elf".into(),
            dump: Some("d.bin".into()),
            addr_only: false,
            json: true,
        };
        assert_eq!(violations_args(&a), os(&["--json", "z.elf", "d.bin"]));
    }

    #[test]
    fn a_root_that_ships_no_script_is_refused_naming_it() {
        let t = tempfile::tempdir().unwrap();
        let e = script_in(t.path(), VIOLATIONS_SCRIPT).unwrap_err();
        assert!(e.contains("scripts/read-violation-record.py"), "{e}");
        assert!(e.contains("nros setup"), "{e}");
    }

    /// The four scripts the verbs run are in this checkout's `scripts/`, the
    /// tree an SDK root ships.
    #[test]
    fn the_checkout_ships_every_script_the_verbs_run() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for s in [
            KNOBS_SCRIPT,
            PRIORITY_PLAN_SCRIPT,
            BOOT_REPORT_SCRIPT,
            VIOLATIONS_SCRIPT,
        ] {
            script_in(&root, s).unwrap();
        }
    }
}
