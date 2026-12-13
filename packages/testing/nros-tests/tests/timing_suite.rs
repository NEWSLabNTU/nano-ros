//! The timing suite under an emulator (#6328, RFC-0151 D9).
//!
//! The suite measures kernel overheads with the DWT cycle counter, and its
//! numbers become a board's measured timing profile through
//! `scripts/bench/timing-log-to-profile.py`. QEMU does not count DWT cycles,
//! and an emulator's timing is not the board's anyway, so a QEMU run must
//! measure NOTHING: the suite reports a dead counter and prints no term, and
//! the writer refuses the run even when the run record claims hardware.
//! Board numbers come only from a run on the board, by an operator.

use std::{process::Command, time::Duration};

use nros_tests::{
    output::{TIMING_SUITE_DEAD_COUNTER, TIMING_SUITE_REFUSED_MARKER, TIMING_SUITE_TERM_MARKER},
    qemu::{MPS2_AN385_ZEPHYR, QemuProcess},
};

#[test]
fn timing_suite_on_an_emulator_measures_nothing_and_the_writer_refuses_it()
-> nros_tests::TestResult<()> {
    let elf =
        nros_tests::fixtures::require_west_fixture("west_timing_suite_mps2", "zephyr/zephyr.elf")?;
    // The Zephyr board's own boot, with no NIC: the image has no network
    // driver (west's own run line says `-net none`).
    let mut qemu = QemuProcess::start(&elf, MPS2_AN385_ZEPHYR.boot()?)?;
    let log = qemu.wait_for_output_pattern(TIMING_SUITE_REFUSED_MARKER, Duration::from_secs(60))?;
    qemu.kill();

    assert!(
        log.contains(TIMING_SUITE_DEAD_COUNTER),
        "no dead-counter line:\n{log}"
    );
    assert!(
        !log.contains(TIMING_SUITE_TERM_MARKER),
        "a dead counter must measure no term:\n{log}"
    );

    // The writer refuses the run, even with a record that says `hardware`.
    let dir = tempfile::tempdir().expect("tempdir");
    let log_path = dir.path().join("suite.log");
    let record = dir.path().join("run.json");
    let out_toml = dir.path().join("profile.toml");
    let out_json = dir.path().join("run-out.json");
    std::fs::write(&log_path, &log).expect("write log");
    std::fs::write(
        &record,
        r#"{"run":"qemu","board":"mps2-an385","runner":"hardware","commit":"x","build":"release","load":"the suite alone"}"#,
    )
    .expect("write record");
    let writer = nros_tests::project_root().join("scripts/bench/timing-log-to-profile.py");
    let out = Command::new("python3")
        .arg(&writer)
        .args([&log_path, &record])
        .arg("p")
        .args([&out_toml, &out_json])
        .output()
        .expect("run the writer");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_eq!(
        out.status.code(),
        Some(1),
        "the writer must refuse: {stderr}"
    );
    assert!(
        stderr.contains("cycle counter"),
        "refused for the wrong reason: {stderr}"
    );
    assert!(
        !out_toml.exists() && !out_json.exists(),
        "a refused run writes nothing"
    );
    Ok(())
}
