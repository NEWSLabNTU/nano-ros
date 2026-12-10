//! The written-name slot fails CLOSED when a second thread stages while it is held.
//!
//! Built with the recorder's own feature set on `nros-rmw-cffi`
//! (`alloc` and `recorder-slot`, no `std`), which is what a metadata probe
//! links, so this exercises the arm the probe actually compiles.
//!
//! Its own test binary, because the contended flag is sticky for the process
//! by design and would refuse every endpoint any later test in the same
//! process created.

use nros_rmw_cffi::written_name::{WrittenNameScope, contended};

/// Thread A holds the slot; thread B tries to stage.
#[test]
fn a_stage_from_another_thread_marks_the_slot_contended() {
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let a = std::thread::spawn(move || {
        let _scope = WrittenNameScope::enter("chatter", "/ns/chatter");
        held_tx.send(()).unwrap();
        done_rx.recv().unwrap();
    });
    held_rx.recv().unwrap();
    assert!(!contended());
    let b = WrittenNameScope::enter("chatter", "/ns/chatter");
    assert!(
        contended(),
        "a stage from another thread must mark the slot contended, even for the same pair"
    );
    drop(b);
    done_tx.send(()).unwrap();
    a.join().unwrap();
}
