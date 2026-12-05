//! phase-596 W8 (#5205): planted failures for `lane-triage-drill.yml`.
//!
//! Nothing here is product code, and no lane but the drill runs it. Each test
//! is one class lane-triage must tell apart, so the drill can show the action
//! it takes for each:
//!
//! * `start_race_*` -- a FLAKE. The two tests claim one shared slot for half
//!   a second each and fail if the other holds it. Under nextest's default
//!   parallelism they overlap and at least one fails; run solo
//!   (`--test-threads=1`, what `flake-triage.py`'s re-run uses) they never
//!   overlap and both pass. That is a real start race, not a coin flip.
//! * `planted_defect` -- a DEFECT. It fails every time, solo included.
//!
//! The drill runs each class in its own job, selected by name, so the flake
//! job never reports the defect and the other way round.

#[cfg(test)]
mod tests {
    use std::{thread::sleep, time::Duration};

    const HOLD: Duration = Duration::from_millis(500);

    /// Holds the shared slot for `HOLD`, and fails if another test already
    /// holds it. nextest runs each test in its own process, so the slot is a
    /// file created exclusively (`create_new`), not a static.
    fn hold_the_slot(who: &str) {
        let slot = std::env::temp_dir().join("lane-triage-drill.slot");
        let mine = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&slot);
        assert!(
            mine.is_ok(),
            "{who}: the slot was already held -- the two start-race tests overlapped \
             (this is the planted flake: it passes with --test-threads=1)"
        );
        sleep(HOLD);
        std::fs::remove_file(&slot).expect("release the slot");
    }

    #[test]
    fn start_race_first() {
        hold_the_slot("start_race_first");
    }

    #[test]
    fn start_race_second() {
        hold_the_slot("start_race_second");
    }

    #[test]
    fn planted_defect() {
        panic!("planted defect: this test fails every time, solo included");
    }
}
