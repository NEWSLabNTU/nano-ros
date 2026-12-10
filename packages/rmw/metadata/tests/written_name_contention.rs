//! The written-name slot fails CLOSED when another thread reads or stages it while it is held.
//!
//! Built with the recorder's own feature set on `nros-rmw-cffi`
//! (`alloc` and `recorder-slot`, no `std`), which is what a metadata probe
//! links, so this exercises the arm the probe actually compiles.
//!
//! Its own test binary, because the contended flag is sticky for the process
//! by design and would refuse every endpoint any later test in the same
//! process created.

use nros_rmw_cffi::written_name::{LOOKUP_LEN, WrittenNameScope, contended, lookup};

/// Thread A holds the slot; thread B runs `f` while A still holds it.
fn while_another_thread_holds(f: impl FnOnce()) {
    let (held_tx, held_rx) = std::sync::mpsc::channel::<()>();
    let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
    let a = std::thread::spawn(move || {
        let _scope = WrittenNameScope::enter("chatter", "/ns/chatter");
        held_tx.send(()).unwrap();
        done_rx.recv().unwrap();
    });
    held_rx.recv().unwrap();
    f();
    done_tx.send(()).unwrap();
    a.join().unwrap();
}

#[test]
fn a_reader_on_another_thread_marks_the_slot_contended_and_reads_nothing() {
    // Same-thread nesting is not a conflict, including an action's endpoints
    // staged again under the action's held name.
    {
        let outer = WrittenNameScope::enter("fib", "/ns/fib");
        let inner = WrittenNameScope::enter("fib/_action/send_goal", "/ns/fib/_action/send_goal");
        let mut buf = [0u8; LOOKUP_LEN];
        assert_eq!(lookup("/ns/fib", &mut buf), Some("fib"));
        assert_eq!(
            lookup("/ns/fib/_action/send_goal", &mut buf),
            Some("fib/_action/send_goal")
        );
        drop(inner);
        drop(outer);
    }
    assert!(!contended(), "nesting on one thread is not a conflict");

    // B stages nothing and only reads, for the same resolved name A holds:
    // it must not borrow A's spelling.
    while_another_thread_holds(|| {
        let mut buf = [0u8; LOOKUP_LEN];
        assert_eq!(
            lookup("/ns/chatter", &mut buf),
            None,
            "borrowed another thread's spelling"
        );
        assert!(
            contended(),
            "a read from another thread must mark the slot contended"
        );
    });
    assert!(
        contended(),
        "the contended flag must stay set for the process"
    );
}
