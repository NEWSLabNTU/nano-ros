//! The E2E safety tail across nano-ros versions, over a live router.
//!
//! The safety tail went from version 1 (the CRC over the payload, 37 bytes) to
//! version 2 (the CRC over the Data ID, the header, the version and the
//! payload, 38 bytes). Mixing versions must keep delivering and must never
//! verify across them: each side reports the other's messages unchecked
//! (`crc_valid = None`). A receiver built without `safety-e2e` must keep each
//! frame's header (its sequence number) from either version.
//!
//! The three programs are the `safety_tail_pairs` compile-check row's
//! (`fixtures/safety-tail-pairs/build.sh`): the same source built against the
//! previous release (the version 1 code as deployed, not an emulation of its
//! wire format) and against this tree, with and without `safety-e2e`. Each
//! pair sends 60 frames; the receiver prints one summary line. Needs
//! `rmw_zenohd` (an absent router is an unmet precondition, not a pass).
// GitHub #6037.

use nros_tests::fixtures::{RequireFixture, ZenohRouter, or_unmet, require_compile_check_bin};
use std::{
    io::{BufRead, BufReader, Read},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

const ROW: &str = "safety_tail_pairs";

fn bin(name: &str) -> std::path::PathBuf {
    require_compile_check_bin(ROW, name).require("the safety-tail pair programs")
}

fn router() -> ZenohRouter {
    if let Some(why) = nros_tests::process::zenohd_unavailable_reason() {
        nros_tests::unmet!("{why}");
    }
    or_unmet(ZenohRouter::start_unique())
}

/// How long the receiver may take to declare its subscription.
const READY_WITHIN: Duration = Duration::from_secs(30);

/// Run `receiver` against `sender` through `locator`; the receiver's summary.
///
/// The sender starts once the receiver says `ready` (its subscription is
/// declared), never after a fixed sleep: under a loaded runner a fixed 1 s was
/// sometimes not enough, and the receiver's own window ran out before the
/// last frames (GitHub #6223, #5363).
fn pair(sender: &str, receiver: &str, locator: &str) -> String {
    let mut sub = Command::new(bin(receiver))
        .args(["sub", locator])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("start the receiver");
    // stderr is read on a thread for the whole run, so the receiver never
    // blocks on a full pipe; the first `ready` line is signalled.
    let stderr = sub.stderr.take().expect("the receiver's stderr");
    let (ready_tx, ready_rx) = mpsc::channel();
    let errs = std::thread::spawn(move || {
        let mut reader = BufReader::new(stderr);
        let mut seen = String::new();
        let mut line = String::new();
        while reader.read_line(&mut line).unwrap_or(0) > 0 {
            if line.trim() == "ready" {
                let _ = ready_tx.send(());
                break;
            }
            seen.push_str(&line);
            line.clear();
        }
        let _ = reader.read_to_string(&mut seen);
        seen
    });
    if ready_rx.recv_timeout(READY_WITHIN).is_err() {
        let _ = sub.kill();
        let _ = sub.wait();
        panic!(
            "{receiver} receiver never said `ready` within {READY_WITHIN:?}: {}",
            errs.join().unwrap_or_default()
        );
    }
    let sent = Command::new(bin(sender))
        .args(["pub", locator])
        .output()
        .expect("run the sender");
    assert!(
        sent.status.success(),
        "{sender} sender failed: {}",
        String::from_utf8_lossy(&sent.stderr)
    );
    let out = sub.wait_with_output().expect("the receiver finishes");
    let stderr = errs.join().unwrap_or_default();
    assert!(out.status.success(), "{receiver} receiver failed: {stderr}");
    let line = String::from_utf8_lossy(&out.stdout).trim().to_string();
    eprintln!("{sender} -> {receiver}: {line}");
    line
}

const VERIFIED: &str = "received=60 crc_ok=60 crc_bad=0 crc_unchecked=0 gaps=0";
const UNCHECKED: &str = "received=60 crc_ok=0 crc_bad=0 crc_unchecked=60 gaps=0";
const HEADER_KEPT: &str = "received=60 with_sequence_number=60";

#[test]
fn each_version_verifies_its_own_frames() {
    let router = router();
    let l = router.locator();
    assert_eq!(
        pair("tailpair_old", "tailpair_old", &l),
        VERIFIED,
        "old -> old"
    );
    assert_eq!(
        pair("tailpair_new", "tailpair_new", &l),
        VERIFIED,
        "new -> new"
    );
}

#[test]
fn mixed_versions_deliver_every_frame_unchecked() {
    let router = router();
    let l = router.locator();
    assert_eq!(
        pair("tailpair_old", "tailpair_new", &l),
        UNCHECKED,
        "a version 2 receiver does not check a version 1 CRC, and drops nothing"
    );
    assert_eq!(
        pair("tailpair_new", "tailpair_old", &l),
        UNCHECKED,
        "a version 1 receiver does not check a version 2 tail, and drops nothing"
    );
}

#[test]
fn a_receiver_without_safety_keeps_the_header_of_either_version() {
    let router = router();
    let l = router.locator();
    assert_eq!(
        pair("tailpair_old", "tailpair_nosafe", &l),
        HEADER_KEPT,
        "old -> no safety"
    );
    assert_eq!(
        pair("tailpair_new", "tailpair_nosafe", &l),
        HEADER_KEPT,
        "new -> no safety"
    );
}
