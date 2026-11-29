//! phase-417 W4.d — `add_sink`'s BOUND, in its own binary.
//!
//! Separate from `named_loggers_levels_and_throttle.rs` on purpose: this test
//! fills the process-global registry to `MAX_ADDED_SINKS`, and the sink list is
//! append-only with no removal (by construction — the read path is lock-free).
//! Sharing a binary with the delivery tests would leave them asserting against
//! whatever slot count ran first.

use nros_log::{LogSink, Record};

#[test]
fn add_sink_refuses_past_its_bound_rather_than_dropping_silently() {
    struct Null;
    impl LogSink for Null {
        fn log(&self, _record: &Record<'_>) {}
    }
    static NULLS: [Null; nros_log::MAX_ADDED_SINKS] = [const { Null }; nros_log::MAX_ADDED_SINKS];

    let mut installed = 0;
    for null in &NULLS {
        if nros_log::add_sink(null) {
            installed += 1;
        }
    }
    assert_eq!(
        installed,
        nros_log::MAX_ADDED_SINKS,
        "add_sink must fill exactly MAX_ADDED_SINKS slots and then refuse"
    );
    assert_eq!(nros_log::added_sink_count(), nros_log::MAX_ADDED_SINKS);
    assert!(
        !nros_log::add_sink(&NULLS[0]),
        "past the bound, add_sink must return false rather than pretend"
    );
    // A text image refuses only for room, never for text: the NeedsText
    // refusal is the compact format's, and this build is text.
    assert!(!nros_log::compact_format());
    assert_eq!(
        nros_log::try_add_sink(&NULLS[0]),
        Err(nros_log::AddSinkError::Full)
    );
}

/// The refusal a compact image gives a sink that needs text names the way
/// back, the same remedy the build refusal for `/rosout` names.
#[test]
fn the_compact_refusal_names_the_way_back() {
    let text = nros_log::AddSinkError::NeedsText.to_string();
    assert!(text.contains("compact format"), "{text}");
    assert!(text.contains("format = \"text\""), "{text}");
    let full = nros_log::AddSinkError::Full.to_string();
    assert!(full.contains("slots are taken"), "{full}");
}
