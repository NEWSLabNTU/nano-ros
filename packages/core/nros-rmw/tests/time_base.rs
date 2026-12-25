//! While the time base is invalid, every E2E age is unknown, so a message on a
//! subscription with a latency bound is late: reported, never passed.
//!
//! One test in its own binary: the time base is process-wide state.
// GitHub #7720.

use nros_rmw::{
    FRESHNESS_STAMP_FLOOR_NS, SafetyValidator,
    companion::{CompanionSender, CompanionVerifier, frame_in},
    set_time_base_valid, time_base_valid,
};

const NOW: i64 = FRESHNESS_STAMP_FLOOR_NS + 86_400_000_000_000;

#[test]
fn an_invalid_time_base_makes_every_age_unknown_and_late() {
    assert!(time_base_valid(), "valid by default");

    // nano-ros's own frames: a fresh message 5 ms old, bound 100 ms.
    let mut native = SafetyValidator::new();
    native.set_max_latency(Some(100));
    let fresh = native.validate_stamped(None, 0, Some(true), NOW - 5_000_000, NOW);
    assert_eq!((fresh.age_ms, fresh.late), (Some(5), false));

    // A companion frame, judged the same way.
    let mut sender = CompanionSender::new(0x0101);
    let mut verifier = CompanionVerifier::new(0x0101);
    let judge = |sender: &mut CompanionSender, verifier: &mut CompanionVerifier| {
        let mut message = [0u8; 64];
        let n = sender
            .write_message((NOW - 5_000_000) as u64, &[1, 2, 3, 4], &mut message)
            .expect("a companion message");
        let frame = frame_in(&message[..n]).expect("its frame");
        verifier
            .verify(&message[frame], None, NOW, Some(100))
            .expect("an intact frame")
            .1
    };
    let ok = judge(&mut sender, &mut verifier);
    assert_eq!((ok.age_ms, ok.late), (Some(5), false));

    set_time_base_valid(false);
    assert!(!time_base_valid());
    let bad = native.validate_stamped(None, 1, Some(true), NOW - 5_000_000, NOW);
    assert_eq!(
        (bad.age_ms, bad.late),
        (None, true),
        "native frame on an invalid time base"
    );
    let bad = judge(&mut sender, &mut verifier);
    assert_eq!(
        (bad.age_ms, bad.late),
        (None, true),
        "companion frame on an invalid time base"
    );
    // A stamp far ahead is no longer a judgeable lead either.
    assert_eq!(nros_rmw::stamp_ahead_ms(NOW + 5_000_000_000, NOW), 0);

    set_time_base_valid(true);
    let again = native.validate_stamped(None, 2, Some(true), NOW - 5_000_000, NOW);
    assert_eq!(
        (again.age_ms, again.late),
        (Some(5), false),
        "judged normally again"
    );
    let again = judge(&mut sender, &mut verifier);
    assert_eq!((again.age_ms, again.late), (Some(5), false));
}
