//! The written-name slot fails CLOSED when two threads stage at once.
//!
//! Built with the recorder's own feature set on `nros-rmw-cffi`
//! (`alloc` and `recorder-slot`, no `std`), which is what a metadata probe
//! links, so this exercises the arm the probe actually compiles.
//!
//! Its own test binary, because the contended flag is sticky for the process
//! by design and would refuse every endpoint any later test in the same
//! process created.

use nros_rmw_cffi::written_name::{LOOKUP_LEN, WrittenNameScope, contended, lookup};

#[test]
fn a_second_thread_staging_another_spelling_marks_the_slot_contended() {
    // Same-thread nesting re-stages the pair already held: not a conflict.
    {
        let outer = WrittenNameScope::enter("chatter", "/ns/chatter");
        let inner = WrittenNameScope::enter("chatter", "/ns/chatter");
        let mut buf = [0u8; LOOKUP_LEN];
        assert_eq!(lookup("/ns/chatter", &mut buf), Some("chatter"));
        drop(inner);
        drop(outer);
    }
    assert!(!contended(), "nesting the same pair is not a conflict");

    // Thread A holds `chatter`; thread B offers `/ns/chatter` for the same
    // resolved name while A still holds it.
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let a = std::thread::spawn(move || {
        let _scope = WrittenNameScope::enter("chatter", "/ns/chatter");
        held_tx.send(()).unwrap();
        done_rx.recv().unwrap();
    });
    held_rx.recv().unwrap();
    let b = WrittenNameScope::enter("/ns/chatter", "/ns/chatter");
    assert!(
        contended(),
        "a different spelling offered for a held slot must mark it contended"
    );
    drop(b);
    done_tx.send(()).unwrap();
    a.join().unwrap();

    // Sticky: the slot is free again, and the flag still says the census
    // cannot be trusted.
    assert!(
        contended(),
        "the contended flag must stay set for the process"
    );
}
