//! Issue #6096, through the real binary: the post-build verbs of `nros image`
//! run on fixtures, from a directory that is no workspace, so the SDK root is
//! the binary's own (the rung an installed toolchain answers with
//! `share/nano-ros`).
//!
//! - `check --knobs` on the island-shaped Zephyr snapshot
//!   (`tests/fixtures/knob-delivery/island-shaped-zephyr`), and on a copy whose
//!   compile line disagrees with the resolver;
//! - `check --priority-plan` on `tests/fixtures/priority-plan/zephyr-derived`,
//!   and on a copy whose generated entry runs another priority;
//! - `boot-report` and `violations` on records the decoders' own fixture
//!   builders write (`make_dump`, `make_record`), and `--addr-only` on an
//!   object file that defines both symbols.

use std::{
    path::{Path, PathBuf},
    process::Command,
};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .ancestors()
        .nth(3)
        .expect("the repo root is three levels above packages/cli/nros-cli")
        .to_path_buf()
}

struct Out {
    code: Option<i32>,
    stdout: String,
    stderr: String,
}

fn nros(cwd: &Path, args: &[&str]) -> Out {
    let out = Command::new(env!("CARGO_BIN_EXE_nros"))
        .args(args)
        .current_dir(cwd)
        .env("NROS_HOME", cwd.join("store"))
        .env("NROS_OFFLINE", "1")
        .env_remove("NROS_WORKSPACE_ROOT")
        .env_remove("NROS_WORKSPACE")
        .output()
        .expect("failed to exec nros");
    Out {
        code: out.status.code(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    }
}

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        let dst = to.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copy_tree(&e.path(), &dst);
        } else {
            std::fs::copy(e.path(), &dst).unwrap();
        }
    }
}

/// Bytes a decoder's own fixture builder writes: `python3 -c` imports the
/// script and prints `expr` (a `bytes`) as hex.
fn py_fixture(script: &str, expr: &str) -> Vec<u8> {
    let path = repo().join("scripts").join(script);
    let code = format!(
        "import importlib.util, sys\n\
         spec = importlib.util.spec_from_file_location('m', {path:?})\n\
         m = importlib.util.module_from_spec(spec); spec.loader.exec_module(m)\n\
         sys.stdout.write(({expr}).hex())\n",
        path = path.display().to_string()
    );
    let out = Command::new("python3")
        .args(["-c", &code])
        .output()
        .expect("python3 is a hard requirement of this repo's lanes");
    assert!(
        out.status.success(),
        "fixture builder failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let hex = String::from_utf8(out.stdout).unwrap();
    (0..hex.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap())
        .collect()
}

#[test]
fn knobs_passes_the_island_shaped_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let fixture = repo().join("tests/fixtures/knob-delivery/island-shaped-zephyr");
    let o = nros(
        tmp.path(),
        &[
            "image",
            "check",
            "--knobs",
            "--build-dir",
            fixture.to_str().unwrap(),
        ],
    );
    assert_eq!(o.code, Some(0), "{}{}", o.stdout, o.stderr);
    assert!(
        o.stdout
            .contains("check-knob-delivery: every knob reached the compile as resolved."),
        "{}",
        o.stdout
    );
}

#[test]
fn knobs_fails_a_build_whose_compile_line_disagrees() {
    let tmp = tempfile::tempdir().unwrap();
    let b = tmp.path().join("build");
    copy_tree(
        &repo().join("tests/fixtures/knob-delivery/island-shaped-zephyr"),
        &b,
    );
    let ninja = b.join("build.ninja");
    let text = std::fs::read_to_string(&ninja).unwrap();
    assert!(text.contains("-DZPICO_MAX_PUBLISHERS=9"), "fixture moved");
    std::fs::write(
        &ninja,
        text.replace("-DZPICO_MAX_PUBLISHERS=9", "-DZPICO_MAX_PUBLISHERS=8"),
    )
    .unwrap();
    let o = nros(
        tmp.path(),
        &[
            "image",
            "check",
            "--knobs",
            "--build-dir",
            b.to_str().unwrap(),
        ],
    );
    assert_eq!(o.code, Some(1), "{}{}", o.stdout, o.stderr);
    // The line a consumer greps for: `  - <what did not arrive>`.
    assert!(
        o.stdout.contains("\n  - -DZPICO_MAX_PUBLISHERS=8 but "),
        "{}",
        o.stdout
    );
}

#[test]
fn knobs_cannot_check_a_dir_that_does_not_exist() {
    let tmp = tempfile::tempdir().unwrap();
    let o = nros(
        tmp.path(),
        &["image", "check", "--knobs", "--build-dir", "no-such-build"],
    );
    assert_eq!(o.code, Some(2), "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("cannot check"), "{}", o.stderr);
}

#[test]
fn priority_plan_passes_the_derived_fixture() {
    let tmp = tempfile::tempdir().unwrap();
    let fixture = repo().join("tests/fixtures/priority-plan/zephyr-derived");
    let o = nros(
        tmp.path(),
        &[
            "image",
            "check",
            "--priority-plan",
            "--build-dir",
            fixture.to_str().unwrap(),
        ],
    );
    assert_eq!(o.code, Some(0), "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("  [ok]   "), "{}", o.stdout);
    assert!(
        o.stdout.contains("the generated entry agrees"),
        "the generated entry was not compared: {}",
        o.stdout
    );
}

#[test]
fn priority_plan_fails_an_entry_that_runs_another_priority() {
    let tmp = tempfile::tempdir().unwrap();
    let b = tmp.path().join("build");
    copy_tree(
        &repo().join("tests/fixtures/priority-plan/zephyr-derived"),
        &b,
    );
    let tu = b.join("demo_entry_nros_main_generated.cpp");
    let text = std::fs::read_to_string(&tu).unwrap();
    std::fs::write(&tu, text.replace(".priority = 5LL", ".priority = 9LL")).unwrap();
    let o = nros(
        tmp.path(),
        &[
            "image",
            "check",
            "--priority-plan",
            "--build-dir",
            b.to_str().unwrap(),
        ],
    );
    assert_eq!(o.code, Some(1), "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.contains("  [FAIL] "), "{}", o.stdout);
    assert!(
        o.stdout.contains("the generated entry runs"),
        "{}",
        o.stdout
    );
}

#[test]
fn priority_plan_cannot_check_a_build_with_no_record() {
    let tmp = tempfile::tempdir().unwrap();
    let o = nros(
        tmp.path(),
        &[
            "image",
            "check",
            "--priority-plan",
            "--build-dir",
            tmp.path().to_str().unwrap(),
        ],
    );
    assert_eq!(o.code, Some(2), "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("nros_priority_plan.json"), "{}", o.stderr);
}

/// An object file defining both records, for `--addr-only`.
fn records_object(dir: &Path) -> PathBuf {
    let c = dir.join("records.c");
    std::fs::write(
        &c,
        "unsigned int NROS_BOOT_REPORT[8] = {1};\n\
         unsigned int NROS_VIOLATION_RECORD[24] = {1};\n",
    )
    .unwrap();
    let o = dir.join("records.o");
    let st = Command::new("cc")
        .arg("-c")
        .arg(&c)
        .arg("-o")
        .arg(&o)
        .status()
        .expect("a C compiler (`cc`) is a hard requirement: rustc links with it");
    assert!(st.success(), "cc -c records.c failed");
    o
}

#[test]
fn boot_report_addr_only_prints_the_symbol_s_address_and_size() {
    let tmp = tempfile::tempdir().unwrap();
    let obj = records_object(tmp.path());
    let o = nros(
        tmp.path(),
        &["image", "boot-report", "--addr-only", obj.to_str().unwrap()],
    );
    assert_eq!(o.code, Some(0), "{}{}", o.stdout, o.stderr);
    // `read -r addr len` reads this line.
    let mut f = o.stdout.split_whitespace();
    let addr = f.next().unwrap();
    assert!(addr.starts_with("0x"), "{}", o.stdout);
    assert_eq!(f.next(), Some("32"), "{}", o.stdout);
}

#[test]
fn boot_report_decodes_a_record() {
    let tmp = tempfile::tempdir().unwrap();
    // Stage 6 is "success". The decoder finds the symbol in the ELF first;
    // the record names no string, so nothing else is read from it.
    let dump = tmp.path().join("report.bin");
    std::fs::write(
        &dump,
        py_fixture("read-boot-report.py", "m.make_dump(stage=6)"),
    )
    .unwrap();
    let elf = records_object(tmp.path());
    let o = nros(
        tmp.path(),
        &[
            "image",
            "boot-report",
            elf.to_str().unwrap(),
            dump.to_str().unwrap(),
        ],
    );
    assert_eq!(o.code, Some(0), "{}{}", o.stdout, o.stderr);
    assert!(o.stdout.starts_with("stage      6  "), "{}", o.stdout);
}

#[test]
fn boot_report_refuses_a_dump_with_no_record() {
    let tmp = tempfile::tempdir().unwrap();
    let dump = tmp.path().join("zeros.bin");
    std::fs::write(&dump, vec![0u8; 512]).unwrap();
    let elf = records_object(tmp.path());
    let o = nros(
        tmp.path(),
        &[
            "image",
            "boot-report",
            elf.to_str().unwrap(),
            dump.to_str().unwrap(),
        ],
    );
    assert_eq!(o.code, Some(2), "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("NO RECORD"), "{}", o.stderr);
}

#[test]
fn violations_addr_only_prints_the_symbol_s_address_and_size() {
    let tmp = tempfile::tempdir().unwrap();
    let obj = records_object(tmp.path());
    let o = nros(
        tmp.path(),
        &["image", "violations", "--addr-only", obj.to_str().unwrap()],
    );
    assert_eq!(o.code, Some(0), "{}{}", o.stdout, o.stderr);
    let mut f = o.stdout.split_whitespace();
    assert!(f.next().unwrap().starts_with("0x"), "{}", o.stdout);
    assert_eq!(f.next(), Some("96"), "{}", o.stdout);
}

fn violations_dump(dir: &Path) -> PathBuf {
    let dump = dir.join("violations.bin");
    std::fs::write(
        &dump,
        py_fixture(
            "read-violation-record.py",
            "m.make_record(2, [('timer-overrun-runtime', '/talker/timer', 7, 5), \
             ('max-latency-runtime', '/listener/chatter', 30, 20), \
             ('timer-overrun-runtime', '/talker/timer', 9, 5)])",
        ),
    )
    .unwrap();
    dump
}

#[test]
fn violations_decodes_a_record_newest_first() {
    let tmp = tempfile::tempdir().unwrap();
    let dump = violations_dump(tmp.path());
    let elf = std::env::current_exe().unwrap();
    let o = nros(
        tmp.path(),
        &[
            "image",
            "violations",
            elf.to_str().unwrap(),
            dump.to_str().unwrap(),
        ],
    );
    assert_eq!(o.code, Some(0), "{}{}", o.stdout, o.stderr);
    let lines: Vec<&str> = o.stdout.lines().collect();
    assert!(
        lines[0].starts_with("violation record: total=3 dropped=1 capacity=2"),
        "{}",
        o.stdout
    );
    assert!(
        lines[1].starts_with("  #3: timer-overrun-runtime fqn#"),
        "{}",
        o.stdout
    );
    assert!(lines[1].ends_with("measured=9 declared=5"), "{}", o.stdout);
    assert!(
        lines[2].starts_with("  #2: max-latency-runtime fqn#"),
        "{}",
        o.stdout
    );
}

#[test]
fn violations_json_is_the_record_as_one_object() {
    let tmp = tempfile::tempdir().unwrap();
    let dump = violations_dump(tmp.path());
    let elf = std::env::current_exe().unwrap();
    let o = nros(
        tmp.path(),
        &[
            "image",
            "violations",
            "--json",
            elf.to_str().unwrap(),
            dump.to_str().unwrap(),
        ],
    );
    assert_eq!(o.code, Some(0), "{}{}", o.stdout, o.stderr);
    // The document, read back by python's json (this crate has no JSON
    // dependency), as `(total, capacity, dropped, [(seq, torn, rule,
    // measured, declared, fqn)])`.
    let read = Command::new("python3")
        .args([
            "-c",
            "import json, sys\n\
             d = json.load(sys.stdin)\n\
             assert d['schema'] == 'nros.image.violations.v1', d['schema']\n\
             r = d['record']\n\
             print(r['total'], r['capacity'], r['dropped'])\n\
             for i in d['items']:\n\
             \x20   print(i['seq'], i['torn'], i['rule'], i['measured'], i['declared'], i['fqn'])\n",
        ])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            use std::io::Write;
            c.stdin.take().unwrap().write_all(o.stdout.as_bytes())?;
            c.wait_with_output()
        })
        .expect("python3");
    assert!(
        read.status.success(),
        "not one JSON object of the schema: {}\n{}",
        String::from_utf8_lossy(&read.stderr),
        o.stdout
    );
    assert_eq!(
        String::from_utf8_lossy(&read.stdout),
        "3 2 1\n\
         3 False timer-overrun-runtime 9 5 None\n\
         2 False max-latency-runtime 30 20 None\n",
        "{}",
        o.stdout
    );
}

#[test]
fn a_decoder_refuses_an_elf_that_does_not_exist() {
    let tmp = tempfile::tempdir().unwrap();
    let o = nros(
        tmp.path(),
        &["image", "violations", "--addr-only", "no-such.elf"],
    );
    assert_eq!(o.code, Some(2), "{}{}", o.stdout, o.stderr);
    assert!(o.stderr.contains("no-such.elf"), "{}", o.stderr);
}
